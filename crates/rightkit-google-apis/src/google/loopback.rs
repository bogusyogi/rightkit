//! A client that talks to a stand-in for Gmail on this computer, for tests of code that sends mail.
//!
//! The address is an argument in code and nothing else: no environment variable, setting or page
//! reaches it, and every other constructor of [`Google`] uses Google's own address. Only this
//! computer's own address is taken, and the client takes no token: its requests carry
//! [`STAND_IN_TOKEN`], so no account's grant can travel to a stand-in.

use super::{Google, GoogleError, Grant};
use rightkit_http::{AddressPolicy, AsyncClient, ClientConfig, ProxyMode, Request};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::OnceLock;

const GMAIL_ORIGIN: &str = "https://gmail.googleapis.com/";
/// The bearer value of every request to a stand-in. It opens nothing.
pub(super) const STAND_IN_TOKEN: &str = "stand-in";

/// The stand-in's address.
#[derive(Clone)]
pub(super) struct Loopback {
    address: SocketAddr,
}

impl Google {
    /// A client whose Gmail calls go to `address`: `http://127.0.0.1:<port>` or `http://[::1]:<port>`,
    /// with nothing after the port. Any other address is refused, a name such as `localhost` included.
    ///
    /// Requests carry a fixed made-up token: there is nothing to refresh, so a 401 is
    /// `GoogleError::Auth`. Calls to any service but Gmail are refused. No proxy is used and no
    /// redirect is followed. [`super::hold_writes`] holds here as everywhere.
    pub fn for_loopback(address: &str) -> Result<Self, GoogleError> {
        let address = address
            .strip_prefix("http://")
            .and_then(|rest| rest.parse::<SocketAddr>().ok())
            .filter(|a| a.port() != 0)
            .filter(|a| a.ip() == Ipv4Addr::LOCALHOST || a.ip() == Ipv6Addr::LOCALHOST)
            .ok_or_else(|| refused("only a loopback address with a port can stand in for Gmail"))?;
        Ok(Self {
            grant: Grant::Loopback(Loopback { address }),
        })
    }
}

impl Loopback {
    /// The request with Gmail's origin replaced by the stand-in's.
    pub(super) fn route(&self, mut req: Request) -> Result<Request, GoogleError> {
        let path = req
            .url
            .strip_prefix(GMAIL_ORIGIN)
            .ok_or_else(|| refused("a loopback client reaches nothing but Gmail's stand-in"))?;
        req.url = format!("http://{}/{path}", self.address);
        Ok(req)
    }
}

/// The transport of loopback clients. It is not [`super::http_client`], which refuses loopback.
pub(super) fn client() -> Result<&'static AsyncClient, String> {
    static CLIENT: OnceLock<Result<AsyncClient, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            AsyncClient::new(ClientConfig {
                proxy: ProxyMode::None,
                max_redirects: 0,
                address_policy: AddressPolicy::public_web().allow_loopback(),
                ..ClientConfig::default()
            })
            .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn refused(why: &str) -> GoogleError {
    GoogleError::Http {
        status: 403,
        body: format!("Not sent: {why}."),
    }
}

#[cfg(test)]
mod tests;
