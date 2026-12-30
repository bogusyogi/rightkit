//! The level-1 account the phone signs up to, or signs in to, before it makes a vault (contract C4, version 1.1).
//!
//! The client is the account service crate's own: it computes the account password's verifier and reads the service's
//! answers. This module is its HTTP ([`HttpTransport`]) and the mapping onto what the phone needs ([`Accounts`]).

use std::time::Duration;

use rightkit_account_client::{self as client, ClientError, Request, Transport};
use rightkit_http::{ClientConfig, RetryPolicy, TrustRoots};
use rightkit_vault_provider::Failure;

/// The one host the client speaks to.
const HOST: &str = "ward.orthiclabs.com";
const MAX_ANSWER_BYTES: usize = 64 * 1024;

/// What a sign-in answers.
pub struct SignedIn {
    pub account_id: String,
    /// The address of the account's vault, when it already has one.
    pub sync_worker_url: Option<String>,
}

/// The two calls the phone needs.
pub trait Accounts {
    /// Makes an account and returns its id.
    fn sign_up(&self, email: &str, account_password: &str) -> Result<String, Failure>;

    fn sign_in(
        &self,
        email: &str,
        account_password: &str,
        totp_code: Option<&str>,
    ) -> Result<SignedIn, Failure>;
}

fn refusal(error: ClientError) -> Failure {
    // The code is stable and names no value; the transport's own text is dropped.
    Failure::new(error.code(), "the account service")
}

/// [`Accounts`] over the account service's client and a transport.
pub struct Service<T>(pub T);

impl<T: Transport> Accounts for Service<T> {
    fn sign_up(&self, email: &str, account_password: &str) -> Result<String, Failure> {
        client::sign_up(&self.0, email, account_password).map_err(refusal)
    }

    fn sign_in(
        &self,
        email: &str,
        account_password: &str,
        totp_code: Option<&str>,
    ) -> Result<SignedIn, Failure> {
        let signed_in =
            client::sign_in(&self.0, email, account_password, totp_code).map_err(refusal)?;
        Ok(SignedIn {
            account_id: signed_in.account_id,
            sync_worker_url: signed_in.sync_worker_url,
        })
    }
}

/// HTTPS to the account service and nowhere else: no redirect is followed, nothing is retried, and the server is checked
/// against the bundled Mozilla roots (the platform verifier needs a set-up of its own on Android).
pub struct HttpTransport(rightkit_http::Client);

impl HttpTransport {
    pub fn new() -> Self {
        Self::with_config(Self::config())
    }

    fn config() -> ClientConfig {
        ClientConfig {
            request_timeout: Duration::from_secs(30),
            max_redirects: 0,
            max_response_bytes: MAX_ANSWER_BYTES,
            retry: RetryPolicy::none(),
            trust: TrustRoots::Bundled,
            https_only: true,
            ..ClientConfig::first_party(vec![HOST.to_string()])
        }
    }

    fn with_config(config: ClientConfig) -> Self {
        Self(rightkit_http::Client::new(config))
    }
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for HttpTransport {
    fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String> {
        let sent = rightkit_http::Request::post(request.url.as_str())
            .header("content-type", "application/json")
            .body(request.body.clone().into_bytes());
        let answer = self
            .0
            .send_any(&sent)
            // The error may quote the request; say nothing of it.
            .map_err(|_| "the account service did not answer".to_string())?;
        Ok((answer.status, answer.body))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use rightkit_http::AddressPolicy;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The network. It records what was sent and answers as told.
    struct Wire {
        status: u16,
        body: &'static str,
        sent: RefCell<Vec<(String, String)>>,
    }

    impl Transport for Wire {
        fn post(&self, request: &Request) -> Result<(u16, Vec<u8>), String> {
            self.sent
                .borrow_mut()
                .push((request.url.clone(), request.body.clone()));
            Ok((self.status, self.body.as_bytes().to_vec()))
        }
    }

    fn service(status: u16, body: &'static str) -> Service<Wire> {
        Service(Wire {
            status,
            body,
            sent: RefCell::default(),
        })
    }

    fn made_up_password() -> String {
        ["made", "up", "account", "words"].join("-")
    }

    #[test]
    fn sign_up_sends_a_verifier_and_never_the_password() -> TestResult {
        let service = service(200, r#"{"account_id":"acct_made_up"}"#);
        let password = made_up_password();
        let id = service
            .sign_up(" Pat@Example.com ", &password)
            .map_err(|f| f.code)?;
        assert_eq!(id, "acct_made_up");
        let sent = service.0.sent.borrow();
        let (url, body) = sent.first().ok_or("nothing sent")?;
        assert_eq!(
            url,
            "https://ward.orthiclabs.com/api/account/v1/signup/email"
        );
        assert!(body.contains("account_pw_verifier") && body.contains("pat@example.com"));
        assert!(!body.contains(&password));
        Ok(())
    }

    #[test]
    fn the_service_s_refusals_keep_their_codes() {
        let password = made_up_password();
        for (status, body, code) in [
            (
                401,
                r#"{"error":{"code":"totp_required"}}"#,
                "totp_required",
            ),
            (401, r#"{"error":{"code":"bad"}}"#, "login_refused"),
            (429, "", "rate_limited"),
            (302, "", "service_error"),
        ] {
            let refused = service(status, body).sign_in("pat@example.com", &password, None);
            assert_eq!(refused.err().map(|f| f.code), Some(code));
        }
    }

    #[test]
    fn a_redirect_is_answered_to_the_client_and_not_followed() -> TestResult {
        let server = TcpListener::bind("127.0.0.1:0")?;
        let port = server.local_addr()?.port();
        let one_answer = std::thread::spawn(move || -> std::io::Result<usize> {
            let (mut stream, _) = server.accept()?;
            // The whole request, body last: a close with bytes unread can take the answer with it.
            let (mut seen, mut read) = ([0u8; 4096], 0);
            while !seen[..read].ends_with(b"{}") {
                match stream.read(&mut seen[read..])? {
                    0 => break,
                    more => read += more,
                }
            }
            stream.write_all(
                b"HTTP/1.1 302 Found\r\nlocation: /elsewhere\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )?;
            Ok(read)
        });
        // The app's own settings, pointed at a plain local server for this test.
        let transport = HttpTransport::with_config(ClientConfig {
            https_only: false,
            address_policy: AddressPolicy::public_web().allow_loopback(),
            ..HttpTransport::config()
        });
        let request = Request {
            url: format!("http://127.0.0.1:{port}/signup/email"),
            body: "{}".to_string(),
        };
        let (status, _) = transport.post(&request)?;
        assert_eq!(status, 302);
        assert!(one_answer.join().map_err(|_| "server thread")?? > 0);
        Ok(())
    }
}
