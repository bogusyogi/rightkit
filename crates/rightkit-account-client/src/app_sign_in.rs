//! Sign-in of a desktop or phone app through the person's own browser (RFC 8252 with PKCE): the app opens a page of the
//! site, where the person is or gets signed in, and the browser comes back with a code only this app can use.

use data_encoding::BASE64URL_NOPAD;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{AppProfile, ClientError, Request};

/// One sign-in under way. Kept in the app's memory; it ends with [`AppSignIn::finish`] or with the app.
pub struct AppSignIn {
    app: &'static AppProfile,
    redirect: String,
    verifier: String,
    state: String,
}

impl AppSignIn {
    /// A phone comes back to the address only its app can claim.
    pub fn on_a_phone(app: &'static AppProfile, random: &[u8; 64]) -> Self {
        Self::to(app, app.app_return.to_owned(), random)
    }

    /// A desktop app comes back to `port` of this computer, where it is listening on `127.0.0.1` already.
    pub fn on_a_computer(app: &'static AppProfile, port: u16, random: &[u8; 64]) -> Self {
        Self::to(app, format!("http://127.0.0.1:{port}/signed-in"), random)
    }

    /// `random` is new for every sign-in and used for nothing else.
    fn to(app: &'static AppProfile, redirect: String, random: &[u8; 64]) -> Self {
        let (verifier, state) = random.split_at(32);
        Self {
            app,
            redirect,
            verifier: BASE64URL_NOPAD.encode(verifier),
            state: BASE64URL_NOPAD.encode(state),
        }
    }

    /// The state a sign-in made from `random` expects back, for a listener that has to know it before it has a port.
    pub fn state_for(random: &[u8; 64]) -> String {
        BASE64URL_NOPAD.encode(random.split_at(32).1)
    }

    /// The page to open in the person's own browser, never in a window of the app.
    pub fn page(&self) -> String {
        let challenge = BASE64URL_NOPAD.encode(&Sha256::digest(self.verifier.as_bytes()));
        // Nothing in the redirect but `:` and `/` needs escaping.
        let redirect = self.redirect.replace(':', "%3A").replace('/', "%2F");
        format!(
            "{}/sign-in/app?redirect_uri={redirect}&code_challenge={challenge}&state={}",
            self.app.app_origin, self.state
        )
    }

    /// What to send the service, given the address the browser came back to. An address of another sign-in, or with
    /// anything but one code and this sign-in's state, is refused, and the sign-in goes on. The answer is read with `read_sign_in`.
    pub fn finish(&self, returned: &str) -> Result<Request, ClientError> {
        let query = returned
            .strip_prefix(&self.redirect)
            .and_then(|rest| rest.strip_prefix('?'))
            .ok_or(ClientError::InvalidInput)?;
        let (mut code, mut state) = (None, None);
        for pair in query.split('&') {
            let slot = match pair.split_once('=') {
                Some(("code", value)) => (&mut code, value),
                Some(("state", value)) => (&mut state, value),
                _ => return Err(ClientError::InvalidInput),
            };
            if slot.0.replace(slot.1).is_some() {
                return Err(ClientError::InvalidInput);
            }
        }
        let code = code.filter(|c| {
            !c.is_empty()
                && c.len() <= 2048
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
        match (code, state) {
            (Some(code), Some(state)) if state == self.state => Ok(self.finish_with(code)),
            _ => Err(ClientError::InvalidInput),
        }
    }

    /// As [`Self::finish`], for a listener that took the address apart and checked the state itself.
    pub fn finish_with(&self, code: &str) -> Request {
        Request {
            url: format!("{}/login/app", self.app.login_base),
            body: json!({
                "code": code,
                "code_verifier": self.verifier,
                "redirect_uri": self.redirect,
            })
            .to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PRANA, WARD};

    #[test]
    fn only_this_sign_ins_own_answer_is_taken() {
        let mut random = [7; 64];
        random[..32].fill(9);
        let (secret, state) = (
            BASE64URL_NOPAD.encode(&[9; 32]),
            BASE64URL_NOPAD.encode(&[7; 32]),
        );
        let begin = || AppSignIn::on_a_computer(&WARD, 50_123, &random);
        let page = begin().page();
        assert!(page.starts_with("https://ward.orthiclabs.com/sign-in/app?redirect_uri=http%3A%2F%2F127.0.0.1%3A50123%2Fsigned-in&code_challenge="));
        assert!(page.ends_with(&state) && !page.contains(&secret));

        assert_eq!(AppSignIn::state_for(&random), state);
        let good = format!("http://127.0.0.1:50123/signed-in?code=abc-_1&state={state}");
        let request = begin().finish(&good);
        assert!(request.is_ok_and(|r| r.url.ends_with("/login/app") && r.body.contains("abc-_1")));
        for bad in [
            format!("http://127.0.0.1:50124/signed-in?code=abc&state={state}"),
            "http://127.0.0.1:50123/signed-in?code=abc&state=other".to_owned(),
            format!("http://127.0.0.1:50123/signed-in?code=&state={state}"),
            format!("http://127.0.0.1:50123/signed-in?code=a&code=b&state={state}"),
            format!("http://127.0.0.1:50123/signed-in?code=a%20b&state={state}"),
            format!("http://127.0.0.1:50123/signed-in?code=a&state={state}&x=1"),
            "http://127.0.0.1:50123/signed-in".to_owned(),
        ] {
            assert!(begin().finish(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_phone_comes_back_to_its_apps_own_address() {
        let page = AppSignIn::on_a_phone(&PRANA, &[1; 64]).page();
        assert!(page.starts_with("https://prana.orthiclabs.com/sign-in/app?redirect_uri=https%3A%2F%2Fprana.orthiclabs.com%2Fsigned-in%2Fapp&"));
    }
}
